//! 浮层：搜索台、运行抽屉、演职员、简介、追更设置。

use std::time::Duration;

use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::{
    Animation, AnimationExt as _, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, Pill, PillTone, Spinner,
    SpinnerSize, TextField,
};

use super::{
    super::{
        model::{Media, Run, RunItemState, RunStatus},
        shell::run_pill,
        state::{Overlay, SearchItem, SearchState, StudioApp},
    },
    detail::person_avatar,
};

/// 渲染当前浮层。
pub fn render(
    app: &StudioApp,
    overlay: &Overlay,
    closing: bool,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let backdrop = gpui_kit::Hsla::from(gpui_kit::rgba(0x05050ad0));

    let content: gpui_kit::AnyElement = match overlay {
        Overlay::Search => search(app, cx).into_any_element(),
        Overlay::RunDrawer(run_id) => drawer(app, run_id, cx).into_any_element(),
        Overlay::Cast(media_id) => cast_dialog(app, media_id, cx).into_any_element(),
        Overlay::Overview(media_id) => overview_dialog(app, media_id, cx).into_any_element(),
        Overlay::Follow(media_id) => follow_dialog(app, media_id, cx).into_any_element(),
        Overlay::ExtensionConfig(_) => extension_config_dialog(app, cx).into_any_element(),
        Overlay::ExtensionGrants(_) => extension_grants_dialog(app, cx).into_any_element(),
        Overlay::None => div().child("").into_any_element(),
    };

    let panel = div()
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
        .child(content);

    let panel = if closing { panel.occlude() } else { panel };

    let panel = if closing {
        panel.with_animation(
            "overlay-panel-out",
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_cubic),
            |panel, progress| panel.opacity(1. - progress).mt(px(6. * progress)),
        )
    } else {
        panel.with_animation(
            "overlay-panel-in",
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_cubic),
            |panel, progress| panel.opacity(progress).mt(px(6. * (1. - progress))),
        )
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
        .on_click(cx.listener(|this, _, window, cx| {
            this.focus_handle.focus(window, cx);
            this.close_overlay(cx);
        }))
        .child(panel)
}

/// 搜索行的缩略图：有海报就显示海报，否则退回标题首字占位。
///
/// 图片绝对定位盖在占位块上：加载中或加载失败时，占位仍然可见，不会出现空白格子。
fn search_thumb(item: &SearchItem, theme: &guyu_ui::GuyuTheme) -> gpui_kit::AnyElement {
    let colors = theme.tokens.colors;
    let placeholder = match item {
        SearchItem::Open { title, .. } => title
            .chars()
            .next()
            .map(|first| first.to_string())
            .unwrap_or_default(),
        SearchItem::Found { .. } => "+".to_owned(),
    };

    div()
        .w(px(40.))
        .h(px(60.))
        .flex_shrink_0()
        .relative()
        .rounded(px(6.))
        .overflow_hidden()
        .bg(colors.surface)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .child(placeholder)
        .when_some(item.poster_url().map(str::to_owned), |tile, url| {
            tile.child(
                // 图片必须给显式尺寸：只写 `inset_0` 时 GPUI 会按图片原始大小布局，
                // 再被 `overflow_hidden` 裁掉一角，看起来像海报被「缩放」坏了。
                gpui_kit::img(url)
                    .absolute()
                    .inset_0()
                    .w_full()
                    .h_full()
                    .object_fit(gpui_kit::ObjectFit::Cover),
            )
        })
        .into_any_element()
}

/// 简介太长时截断，避免把弹层撑高。
fn clip_text(text: &str, max_chars: usize) -> String {
    let mut clipped: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        clipped.push('…');
    }
    clipped
}

fn search(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let items = app.search_items();
    let selected_index = app.search_index.min(items.len().saturating_sub(1));
    let library_count = items
        .iter()
        .filter(|item| matches!(item, SearchItem::Open { .. }))
        .count();
    let found_count = items.len() - library_count;

    // 片库已有作品和数据源作品是两种集合：分成两组并各自带标题，
    // 不混成一张没有说明的列表。
    let mut children: Vec<gpui_kit::AnyElement> = Vec::new();
    let mut group: Option<&str> = None;
    for (index, item) in items.iter().enumerate() {
        let in_library = matches!(item, SearchItem::Open { .. });
        let heading = if in_library { "剧场" } else { "数据源" };
        if group != Some(heading) {
            let count = if in_library {
                library_count
            } else {
                found_count
            };
            children.push(section_header(heading, count, &theme).into_any_element());
            group = Some(heading);
        }

        let selected = index == selected_index;
        let label = item.accessible_label();
        let subtitle = item.subtitle().to_owned();
        let item_id = item.element_id();
        let badge = match item {
            SearchItem::Open { in_library, .. } => {
                Some((SearchItem::open_badge(*in_library), PillTone::Success))
            }
            // 数据源里的作品还没进片库：用中性色标出，避免和「在剧场」混淆。
            SearchItem::Found { .. } => Some(("未加入", PillTone::Neutral)),
        };
        let overview = item
            .overview()
            .map(|text| clip_text(text.trim(), 50))
            .filter(|text| !text.is_empty());

        // 用真按钮承载：指针、Tab、Enter 与读屏激活走同一条路径。
        children.push(
            CardButton::new(item_id.clone(), label)
                .description(subtitle.clone())
                .selected(selected)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_search_item(index, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.))
                        .w_full()
                        .px(px(16.))
                        .py(px(10.))
                        // 选中态用背景 + 左侧竖条两路表达，不只靠颜色。
                        .bg(if selected {
                            colors.secondary
                        } else {
                            colors.background.alpha(0.)
                        })
                        .border_l_2()
                        .border_color(if selected {
                            theme.status.accent
                        } else {
                            theme.status.accent.alpha(0.)
                        })
                        .child(search_thumb(item, &theme))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(13.)).child(match item {
                                    SearchItem::Open { title, .. } => title.clone(),
                                    SearchItem::Found { title, .. } => title.clone(),
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(colors.muted_foreground)
                                        .child(subtitle.clone()),
                                )
                                .when_some(overview, |column, text| {
                                    column.child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(colors.muted_foreground)
                                            .child(text),
                                    )
                                }),
                        )
                        .when_some(badge, |row, (text, tone)| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .pt(px(1.))
                                    .child(Pill::new(text).tone(tone)),
                            )
                        }),
                )
                .into_any_element(),
        );
    }

    let rows = div()
        // 列表语义：读屏会把这一组当成可选项，而不是散落的文字。
        .id("search-results")
        .role(gpui_kit::Role::List)
        .aria_label("搜索结果")
        .flex()
        .flex_col()
        .children(children);

    div()
        .flex()
        .flex_col()
        .w(px(720.))
        .child(
            div()
                .id("search-field-row")
                .p(px(14.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus_search_input(window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    TextField::new("search-field", &app.search_input)
                        .height(44.)
                        .aria_label("搜索或点播"),
                ),
        )
        .child(search_row(app, cx))
        .child(div().h(px(1.)).bg(colors.border))
        .child(rows)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child("↑↓ 选择 · Enter 打开或加入媒体库 · Esc 关闭"),
                )
                // 浮层只放下最匹配的几条；真的搜过且有结果时，才给一条进入
                // 完整页面（带分组与筛选）的路。空关键字下片库默认条目不算搜索结果。
                .when(
                    !items.is_empty() && !app.query.trim().is_empty(),
                    |footer| {
                        footer.child(
                            Button::new("search-show-all")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::XSmall)
                                .label("查看全部结果")
                                .accessibility_label("查看全部结果")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_search_page(window, cx);
                                })),
                        )
                    },
                ),
        )
}

/// 搜索结果的分组标题：说明这一组是什么、有几条。
fn section_header(title: &str, count: usize, theme: &guyu_ui::GuyuTheme) -> gpui_kit::AnyElement {
    div()
        .px(px(16.))
        .pt(px(10.))
        .pb(px(6.))
        .text_size(px(10.5))
        .text_color(theme.tokens.colors.muted_foreground)
        .child(format!("{title} · {count}"))
        .into_any_element()
}

/// 数据源搜索状态。
///
/// 命中的作品已经作为列表项出现在下面，这里只说明当前状态与结果数量，
/// 不再单独列一遍可点选项。
fn search_row(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    let content: gpui_kit::AnyElement = match &app.search {
        SearchState::Idle => div().into_any_element(),
        SearchState::Loading => div()
            .flex()
            .items_center()
            .gap(px(8.))
            // 转圈图标 + 文字：查询期间没有可加入的条目，别让人误以为已经搜完。
            .child(Spinner::new("search-spinner").size(SpinnerSize::Small))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(colors.muted_foreground)
                    .child("正在查询数据源…"),
            )
            .into_any_element(),
        SearchState::Failed(message) => {
            search_note(format!("数据源查询失败：{message}"), theme.status.danger)
        }
        SearchState::Ready(items) if items.is_empty() => {
            search_note("数据源没有匹配到这部片子", colors.muted_foreground)
        }
        SearchState::Ready(items) => {
            let new_items = app.search_new_count();
            if new_items == 0 {
                search_note(
                    "匹配到的作品都已在剧场，打开上面的条目即可",
                    colors.muted_foreground,
                )
            } else {
                search_note(
                    format!(
                        "数据源匹配到 {} 部作品，选一条加入媒体库（{} 部未加入）",
                        items.len(),
                        new_items
                    ),
                    colors.muted_foreground,
                )
            }
        }
    };

    div()
        .px(px(16.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .border_b_1()
        .border_color(colors.border)
        .child(content)
}

/// 数据源区的一行提示文字。
fn search_note(
    text: impl Into<gpui_kit::SharedString>,
    color: gpui_kit::Hsla,
) -> gpui_kit::AnyElement {
    div()
        .text_size(px(11.5))
        .text_color(color)
        .child(text.into())
        .into_any_element()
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
        .unwrap_or_else(|| run.title.clone());
    let steps = ["搜索", "校验", "决策", "转存", "下载", "发布"];
    let run_id = run.id.clone();
    let failed = run.summary().failed;
    // 电影没有分集，失败时 failed 计数为 0；整条运行失败也要给重试入口。
    let retry_label = if failed > 0 {
        format!("重试失败集（{failed}）")
    } else {
        "重试".to_owned()
    };
    let redemand_accessibility = format!("用当前方案重新点播 {media_title}");
    let redemand_run_id = run_id.clone();
    let now = super::super::model::now_ms();
    let coverage = run.coverage_label();
    let missing = run.missing_episodes();
    let summary = if missing.is_empty() {
        run.message.clone()
    } else {
        let suffix = if run.done_episodes().is_empty() {
            ""
        } else {
            "；已找到的集会继续入库"
        };
        format!(
            "自动匹配后{}没有找到可用资源{suffix}",
            run.season_episodes_label(&missing)
        )
    };
    let events: Vec<&super::super::model::RunEventEntry> = app
        .run_events
        .iter()
        .filter(|entry| entry.run_id == run.id)
        .take(8)
        .collect();
    let transfer = run.transfer.as_ref();

    div()
        .id("run-drawer")
        .flex()
        .flex_col()
        .w(px(600.))
        .max_h(px(700.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_start()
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
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(18.))
                                .text_ellipsis()
                                .child(media_title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(format!(
                                    "{} · {} · 更新于 {}",
                                    run.season_label(),
                                    run.episode_label(),
                                    run.updated_label(now)
                                )),
                        ),
                )
                .child(run_pill(run.status))
                .child(
                    Button::new("run-drawer-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .accessibility_label("关闭运行详情")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss(window, cx);
                        })),
                ),
        )
        // 标题与操作栏固定，只有正文滚动。正文内容不参与收缩：
        // 活动累积到超过上限时出现滚动条，而不是把底部的重试按钮压扁。
        .child(
            div()
                .id("run-drawer-scroll")
                .flex()
                .flex_col()
                .min_h(px(0.))
                .max_h(px(560.))
                .overflow_y_scroll()
                .child(
                    div()
                        .id("run-drawer-sections")
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap(px(18.))
                        .p(px(16.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .p(px(12.))
                                .rounded(theme.tokens.radius.sm)
                                .bg(colors.secondary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_size(px(11.5))
                                                .text_color(colors.muted_foreground)
                                                .child(if run.step_label.is_empty() {
                                                    run.status.label().to_owned()
                                                } else {
                                                    run.step_label.clone()
                                                }),
                                        )
                                        .when(!coverage.is_empty(), |line| {
                                            line.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(10.5))
                                                    .text_color(colors.muted_foreground)
                                                    .child(coverage),
                                            )
                                        }),
                                )
                                .when(!summary.is_empty(), |card| {
                                    card.child(
                                        div()
                                            .w_full()
                                            .min_w(px(0.))
                                            .whitespace_normal()
                                            .text_size(px(11.))
                                            .text_color(if run.status == RunStatus::Failed {
                                                theme.status.danger
                                            } else {
                                                colors.muted_foreground
                                            })
                                            .child(summary),
                                    )
                                })
                                .when_some(transfer, |card, transfer| {
                                    let ratio = transfer.ratio().unwrap_or(0.);
                                    card.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(5.))
                                            .pt(px(2.))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .text_size(px(10.5))
                                                    .text_color(colors.muted_foreground)
                                                    .child(transfer.summary())
                                                    .child(format!("{:.0}%", ratio * 100.)),
                                            )
                                            .child(
                                                div()
                                                    .h(px(3.))
                                                    .w_full()
                                                    .rounded_full()
                                                    .bg(colors.surface)
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(gpui_kit::relative(ratio))
                                                            .rounded_full()
                                                            .bg(theme.status.accent),
                                                    ),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(section_label("步骤", &theme))
                                .child(div().flex().flex_col().gap(px(5.)).children(
                                    steps.iter().enumerate().map(|(index, step)| {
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
                                    }),
                                )),
                        )
                        .when(!run.items.is_empty(), |body| {
                            body.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(section_label("分集", &theme))
                                    .child(div().flex().flex_wrap().gap(px(5.)).children(
                                        run.items.iter().map(|item| {
                                            let tone = match item.state {
                                                RunItemState::Done => theme.status.success,
                                                RunItemState::Running => theme.status.running,
                                                RunItemState::Failed => theme.status.danger,
                                                RunItemState::Pending => colors.muted_foreground,
                                            };
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .px(px(7.))
                                                .py(px(3.))
                                                .rounded(theme.tokens.radius.sm)
                                                .border_1()
                                                .border_color(colors.border)
                                                .text_size(px(10.5))
                                                .text_color(tone)
                                                .child(run.season_episodes_label(&[item.episode]))
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .child(item.state.label()),
                                                )
                                        }),
                                    )),
                            )
                        })
                        .when(run.status == RunStatus::Parked, |body| {
                            body.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(section_label("等待选择资源", &theme))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(colors.muted_foreground)
                                            .whitespace_normal()
                                            .child("自动匹配没有覆盖全部目标集，选一条继续。"),
                                    )
                                    .child(div().flex().flex_col().gap(px(6.)).children(
                                        run.candidates.iter().map(|candidate| {
                                            let coverage = if candidate.episodes.is_empty() {
                                                "覆盖未知".to_owned()
                                            } else {
                                                format!("覆盖 {} 集", candidate.episodes.len())
                                            };
                                            let missing = if candidate.missing.is_empty() {
                                                String::new()
                                            } else {
                                                format!(
                                                    " · 缺{}",
                                                    run.season_episodes_label(&candidate.missing)
                                                )
                                            };
                                            let candidate_id = candidate.id.clone();
                                            let run_id = run.id.clone();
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
                                                        .min_w(px(0.))
                                                        .child(
                                                            div()
                                                                .text_size(px(12.))
                                                                .text_ellipsis()
                                                                .child(candidate.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(10.5))
                                                                .text_color(colors.muted_foreground)
                                                                .child(format!(
                                                                    "{} · {} · {}{}",
                                                                    candidate.source,
                                                                    candidate.size,
                                                                    coverage,
                                                                    missing
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(format!(
                                                        "candidate-pick-{candidate_id}"
                                                    ))
                                                    .variant(ButtonVariant::Outline)
                                                    .size(ButtonSize::XSmall)
                                                    .label("选用")
                                                    .accessibility_label(format!(
                                                        "选用候选 {}",
                                                        candidate.name
                                                    ))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.confirm_candidate(
                                                            &run_id,
                                                            &candidate_id,
                                                            cx,
                                                        );
                                                    })),
                                                )
                                        }),
                                    )),
                            )
                        })
                        .when(!events.is_empty(), |body| {
                            body.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(section_label("活动", &theme))
                                    .children(events.iter().map(|entry| {
                                        div()
                                            .flex()
                                            .items_start()
                                            .gap(px(8.))
                                            .text_size(px(10.5))
                                            .text_color(colors.muted_foreground)
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .w(px(52.))
                                                    .child(entry.at.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.))
                                                    .whitespace_normal()
                                                    .child(entry.message.clone()),
                                            )
                                    })),
                            )
                        }),
                ),
        )
        .when(failed > 0 || run.status == RunStatus::Failed, |drawer| {
            drawer.child(
                div()
                    .id("run-drawer-footer")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        Button::new("drawer-redemand")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .flex_none()
                            .label("用当前方案重新点播")
                            .accessibility_label(redemand_accessibility)
                            .disabled(app.demanding.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.redemand_run(&redemand_run_id, cx);
                            })),
                    )
                    .child(
                        Button::new("drawer-retry")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .flex_none()
                            .label(retry_label)
                            .accessibility_label(format!("重试 {media_title}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_run(&run_id, cx);
                            })),
                    ),
            )
        })
        .into_any_element()
}

fn section_label(text: &str, theme: &guyu_ui::GuyuTheme) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .text_color(theme.tokens.colors.muted_foreground)
        .child(text.to_owned())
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
                        .child(person_avatar(person, 44.))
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
                            this.close_overlay(cx);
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

/// 扩展配置弹层：按扩展声明的字段渲染输入。
///
/// 秘密字段永远不回显原文，只显示「已设置 / 未设置」；留空提交表示保持原值。
fn extension_config_dialog(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let Some(editor) = app.extension_config.as_ref() else {
        return div().child("").into_any_element();
    };

    let rows = div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .children(editor.fields.iter().map(|field| {
            let mut row = div().flex().flex_col().gap(px(6.)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).child(field.label.clone()))
                    .when(field.required, |line| {
                        line.child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.status.accent)
                                .child("必填"),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(colors.muted_foreground)
                            .child(field.key.clone()),
                    ),
            );

            if let Some(description) = field.description.clone() {
                row = row.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child(description),
                );
            }

            let control: gpui_kit::AnyElement = match field.value_type {
                guyu_client::ConfigValueType::Bool => {
                    let enabled = editor.booleans.get(&field.key).copied().unwrap_or(false);
                    let key = field.key.clone();
                    Button::new(format!("cfg-bool-{}", field.key))
                        .variant(if enabled {
                            ButtonVariant::Default
                        } else {
                            ButtonVariant::Outline
                        })
                        .size(ButtonSize::Small)
                        .selected(enabled)
                        .label(if enabled { "已开启" } else { "已关闭" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(editor) = this.extension_config.as_mut() {
                                let next =
                                    editor.booleans.get(&key).copied().unwrap_or(false) ^ true;
                                editor.booleans.insert(key.clone(), next);
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                guyu_client::ConfigValueType::Enum => {
                    let options = field.options.clone();
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(options.into_iter().map(|option| {
                            let key = field.key.clone();
                            let value = option.value.clone();
                            let current = editor
                                .text_field(&key)
                                .map(|input| input.read(cx).value().to_string());
                            let selected = current.as_deref() == Some(value.as_str());
                            let option_label = option.label.clone();
                            Button::new(format!("cfg-enum-{}-{}", field.key, option.value))
                                .variant(if selected {
                                    ButtonVariant::Default
                                } else {
                                    ButtonVariant::Outline
                                })
                                .size(ButtonSize::XSmall)
                                .selected(selected)
                                .label(option_label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(input) = this
                                        .extension_config
                                        .as_ref()
                                        .and_then(|editor| editor.inputs.get(&key))
                                    {
                                        input.update(cx, |state, cx| {
                                            state.set_value(value.clone(), window, cx)
                                        });
                                    }
                                    cx.notify();
                                }))
                                .into_any_element()
                        }))
                        .into_any_element()
                }
                _ => {
                    let Some(input) = editor.text_field(&field.key) else {
                        return row.into_any_element();
                    };
                    let secret = field.value_type == guyu_client::ConfigValueType::Secret;
                    let hint = if secret {
                        let configured = editor
                            .configured_secrets
                            .get(&field.key)
                            .copied()
                            .unwrap_or(false);
                        if configured {
                            Some("已设置；留空表示保持不变".to_owned())
                        } else {
                            Some("未设置；填写后保存".to_owned())
                        }
                    } else {
                        field
                            .default
                            .as_ref()
                            .map(|value| format!("默认 {}", value_text(value)))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(TextField::new(format!("cfg-{}", field.key), input))
                        .children(hint.map(|hint| {
                            div()
                                .text_size(px(10.))
                                .text_color(colors.muted_foreground)
                                .child(hint)
                        }))
                        .into_any_element()
                }
            };

            row = row.child(control);
            row.into_any_element()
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
                        .child(format!("{} · 配置", editor.label))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(editor.extension.clone()),
                        ),
                )
                .child(div().flex_1())
                .child(
                    Button::new("cfg-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_extension_config(cx);
                        })),
                ),
        )
        .when(editor.loading, |panel| {
            panel.child(
                div()
                    .text_size(px(11.5))
                    .text_color(colors.muted_foreground)
                    .child("正在读取当前配置…"),
            )
        })
        .when_some(editor.error.clone(), |panel, error| {
            panel.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .child(rows)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child("配置保存在宿主；秘密字段不会回显原文"),
                )
                .child(div().flex_1())
                .child(
                    Button::new("cfg-save")
                        .size(ButtonSize::Medium)
                        .disabled(editor.saving || editor.loading)
                        .loading(editor.saving)
                        .label("保存")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_extension_config(cx);
                        })),
                ),
        )
        .into_any_element()
}

/// 把 JSON 值渲染成一行可读文本。
fn value_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// 能力授权弹层：调用扩展之前先让用户批准它申请的能力。
///
/// 只展示扩展声明过的能力与域名，用户不能批准超出声明的范围。
fn extension_grants_dialog(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let Some(editor) = app.grant_editor.as_ref() else {
        return div().child("").into_any_element();
    };

    let rows = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .children(editor.capabilities.iter().map(|capability| {
            let id = capability.id.clone();
            let selected = editor.is_selected(&capability.id);
            let already = editor.is_saved(&capability.id);
            // `http.fetch` 的域名来自扩展地址配置；地址没填时没有可批准的范围。
            let grantable = editor.is_grantable(&capability.id);
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(12.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(if selected {
                    theme.status.accent.alpha(0.55)
                } else {
                    colors.border
                })
                .bg(colors.secondary)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .child(capability_label(&capability.id)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(colors.muted_foreground)
                                .child(capability.id.clone()),
                        )
                        .child(div().flex_1())
                        .when(already, |line| {
                            line.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.status.success)
                                    .child("已批准"),
                            )
                        })
                        .child({
                            let click_id = id.clone();
                            Button::new(format!("grant-toggle-{}", capability.id))
                                .variant(if selected {
                                    ButtonVariant::Default
                                } else {
                                    ButtonVariant::Outline
                                })
                                .size(ButtonSize::XSmall)
                                .selected(selected)
                                .disabled(!grantable)
                                .label(if !grantable {
                                    "待配置"
                                } else if selected {
                                    "允许"
                                } else {
                                    "拒绝"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_grant(&click_id, cx);
                                }))
                        }),
                )
                .when(!capability.hosts.is_empty(), |card| {
                    card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(colors.muted_foreground)
                                    .child("允许访问的域名"),
                            )
                            .children(capability.hosts.iter().map(|host| {
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors.foreground)
                                    .child(format!("· {host}"))
                            })),
                    )
                })
                .when(!grantable, |card| {
                    card.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.status.parked)
                            .child("地址还没配置：点下面的「去配置」填写并保存"),
                    )
                })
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
                        .child(format!("{} · 需要授权", editor.label))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(format!("{} 在调用前需要你批准这些能力", editor.extension)),
                        ),
                )
                .child(div().flex_1())
                .child(
                    Button::new("grant-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.decline_grants(cx);
                        })),
                ),
        )
        .when_some(editor.error.clone(), |panel, error| {
            panel.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .child(rows)
        .when_some(editor.blocked_hint(), |panel, hint| {
            panel.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.status.parked)
                    .child(hint),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child("批准记录保存在宿主；可以随时改回"),
                )
                .child(div().flex_1())
                .when(editor.blocked, |footer| {
                    footer.child(
                        Button::new("grant-configure")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Medium)
                            .label("去配置")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.configure_blocked_extension(window, cx);
                            })),
                    )
                })
                .child(
                    Button::new("grant-decline")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Medium)
                        .label("取消")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.decline_grants(cx);
                        })),
                )
                .child(
                    Button::new("grant-save")
                        .size(ButtonSize::Medium)
                        .disabled(editor.saving || editor.blocked)
                        .loading(editor.saving)
                        .label("允许并继续")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_grants(cx);
                        })),
                ),
        )
        .into_any_element()
}

/// 能力 ID 的中文说明。未知能力直接显示 ID。
fn capability_label(id: &str) -> String {
    match id {
        "http.fetch" => "访问网络".to_owned(),
        "kv.self" => "读写自己的键值存储".to_owned(),
        "fs.stage.download" => "写入暂存区（下载）".to_owned(),
        "fs.stage.upload" => "读取暂存区（上传）".to_owned(),
        "fs.stage.read" => "读取暂存区".to_owned(),
        "fs.stage.write" => "写入暂存区".to_owned(),
        "fs.library.read" => "读取媒体库".to_owned(),
        "fs.library.write" => "写入媒体库".to_owned(),
        other => other.to_owned(),
    }
}
