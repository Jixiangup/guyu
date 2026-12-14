//! 运行页：需要处理的事项 + 六条流水线泳道 + 事件流。

use std::time::Duration;

use gpui_kit::{
    BoxShadow, Context, IntoElement, ParentElement as _, Styled as _, Window,
    base::{Transition, transition},
    div, hsla,
    prelude::FluentBuilder as _,
    px,
};
use guyu_ui::{ActiveTheme as _, CardButton, EmptyState};

use super::super::{
    model::{Run, RunStatus},
    state::StudioApp,
};
use super::profiles::subnav;

/// 流水线阶段，与宿主方案顺序一致。
pub const LANES: [&str; 6] = ["搜索", "校验", "决策", "转存", "下载", "发布"];

/// 运行所处的泳道下标。
pub fn lane_of(run: &Run) -> usize {
    match run.status {
        super::super::model::RunStatus::Queued => 0,
        super::super::model::RunStatus::Parked => 2,
        super::super::model::RunStatus::Running => run.step_index.min(LANES.len() - 1),
        _ => 0,
    }
}

/// 渲染运行页。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let active = app.active_runs();
    let attention = app.attention_runs();
    let done = app
        .media
        .iter()
        .map(|media| media.library_total())
        .sum::<usize>();

    let board = div()
        .flex()
        .gap(px(10.))
        .children(LANES.iter().enumerate().map(|(index, lane)| {
            let runs: Vec<&&Run> = active.iter().filter(|run| lane_of(run) == index).collect();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(280.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .border_b_1()
                        .border_color(colors.border)
                        .child(div().text_size(px(11.5)).child(*lane)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(10.))
                        .when(runs.is_empty(), |body| {
                            body.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(56.))
                                    .rounded(theme.tokens.radius.sm)
                                    .border_1()
                                    .border_color(colors.border)
                                    .text_size(px(11.))
                                    .text_color(colors.muted_foreground)
                                    .child("空闲"),
                            )
                        })
                        .children(runs.into_iter().map(|run| {
                            let media_title = app
                                .media(&run.media_id)
                                .map(|media| media.title.clone())
                                .unwrap_or_else(|| run.title.clone());
                            let run_id = run.id.clone();
                            let hover_id = run.id.clone();
                            let app_entity = cx.entity();
                            let hovered = app.hovered_run.as_deref() == Some(run.id.as_str());
                            let hover_progress = transition(
                                ("run-hover", run.id.clone()),
                                if hovered { 1. } else { 0. },
                                Transition::new(Duration::from_millis(150)),
                                window,
                                cx,
                            );
                            let mut card = CardButton::new(
                                format!("lane-{run_id}"),
                                format!("查看运行 {media_title} · {}", run.episode_label()),
                            )
                            .on_hover(move |is_hovered, _, cx| {
                                let hover_id = hover_id.clone();
                                app_entity.update(cx, |this, cx| {
                                    if *is_hovered {
                                        this.hovered_run = Some(hover_id.clone());
                                    } else if this.hovered_run.as_deref() == Some(hover_id.as_str())
                                    {
                                        this.hovered_run = None;
                                    }
                                    cx.notify();
                                });
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay =
                                    super::super::state::Overlay::RunDrawer(run_id.clone());
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.))
                                    .w_full()
                                    .p(px(11.))
                                    .rounded(theme.tokens.radius.sm)
                                    .bg(colors.secondary)
                                    .child(div().text_size(px(12.5)).child(media_title))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(colors.muted_foreground)
                                            .child(run.episode_label()),
                                    ),
                            )
                            .top(px(-2. * hover_progress));
                            if hover_progress > 0.001 {
                                card.style().box_shadow = Some(vec![
                                    BoxShadow::new(
                                        px(0.),
                                        px(6. * hover_progress),
                                        hsla(0., 0., 0., 0.20 * hover_progress),
                                    )
                                    .blur_radius(px(14. * hover_progress)),
                                ]);
                            }
                            card
                        })),
                )
        }));

    let attention_row = div()
        .flex()
        .flex_wrap()
        .gap(px(10.))
        .children(attention.iter().map(|run| {
            let title = app
                .media(&run.media_id)
                .map(|media| media.title.clone())
                .unwrap_or_else(|| run.title.clone());
            let run_id = run.id.clone();
            let hover_id = run.id.clone();
            let app_entity = cx.entity();
            let hovered = app.hovered_run.as_deref() == Some(run.id.as_str());
            let hover_progress = transition(
                ("run-attention-hover", run.id.clone()),
                if hovered { 1. } else { 0. },
                Transition::new(Duration::from_millis(150)),
                window,
                cx,
            );
            CardButton::new(
                format!("attention-{run_id}"),
                format!("处理 {title}：{}", run.message),
            )
            .on_hover(move |is_hovered, _, cx| {
                let hover_id = hover_id.clone();
                app_entity.update(cx, |this, cx| {
                    if *is_hovered {
                        this.hovered_run = Some(hover_id.clone());
                    } else if this.hovered_run.as_deref() == Some(hover_id.as_str()) {
                        this.hovered_run = None;
                    }
                    cx.notify();
                });
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.overlay = super::super::state::Overlay::RunDrawer(run_id.clone());
                cx.notify();
            }))
            .top(px(-2. * hover_progress))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(13.))
                    .rounded(theme.tokens.radius.md)
                    .border_1()
                    .border_color(colors.border)
                    .child(div().text_size(px(13.)).child(title))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted_foreground)
                            .child(run.message.clone()),
                    ),
            )
        }));

    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(40.))
        .py(px(32.))
        .child(subnav(app, cx))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(12.))
                .child(div().text_size(px(32.)).child("运行"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 个进行中", active.len())),
                )
                .child(div().flex_1())
                .child(
                    div().flex().gap(px(22.)).children(
                        [
                            ("已入库", done.to_string()),
                            ("进行中", active.len().to_string()),
                            ("待处理", attention.len().to_string()),
                        ]
                        .map(|(label, value)| {
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(colors.muted_foreground)
                                        .child(label),
                                )
                                .child(div().text_size(px(20.)).child(value))
                        }),
                    ),
                ),
        )
        .when(attention.is_empty() && active.is_empty(), |page| {
            page.child(
                EmptyState::new("runs-empty", "还没有运行记录")
                    .description("从媒体详情页点播后，这里会出现执行进度"),
            )
        })
        .when(!attention.is_empty(), |page| page.child(attention_row))
        .when(!active.is_empty(), |page| {
            page.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(18.))
                    .child(div().flex_1().min_w(px(0.)).child(board))
                    .child(event_rail(app, cx)),
            )
        })
}

/// 运行事件列：真实事件流，连接后随宿主推送更新。
fn event_rail(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    let content = if app.run_events.is_empty() {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .py(px(18.))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(colors.muted_foreground)
                    .child("还没有事件"),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(colors.muted_foreground)
                    .child("连接宿主后，任务进度会实时出现在这里。"),
            )
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(app.run_events.iter().map(|entry| {
                let tone = match entry.status {
                    RunStatus::Queued => theme.status.queued,
                    RunStatus::Running => theme.status.running,
                    RunStatus::Parked => theme.status.parked,
                    RunStatus::Done => theme.status.success,
                    RunStatus::Partial => theme.status.parked,
                    RunStatus::Failed => theme.status.danger,
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(34.))
                            .text_size(px(10.))
                            .text_color(colors.muted_foreground)
                            .child(entry.at.clone()),
                    )
                    .child(div().mt(px(4.)).size(px(5.)).rounded_full().bg(tone))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(div().text_size(px(11.5)).child(entry.title.clone()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors.muted_foreground)
                                    .child(entry.message.clone()),
                            ),
                    )
            }))
            .into_any_element()
    };

    div()
        .flex()
        .flex_none()
        .flex_col()
        .w(px(260.))
        .rounded(theme.tokens.radius.md)
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(12.))
                .py(px(10.))
                .border_b_1()
                .border_color(colors.border)
                .child(div().text_size(px(11.5)).child("事件"))
                .child(div().size(px(5.)).rounded_full().bg(if app.events_live {
                    theme.status.success
                } else {
                    theme.status.queued
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(12.))
                .child(content),
        )
}
