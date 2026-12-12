//! 运行页：需要处理的事项 + 六条流水线泳道 + 事件流。

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, CardButton, EmptyState};

use super::super::{model::Run, state::StudioApp};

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
pub fn render(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let active = app.active_runs();
    let attention = app.attention_runs();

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
                                .unwrap_or_default();
                            let run_id = run.id.clone();
                            CardButton::new(
                                format!("lane-{run_id}"),
                                format!("查看运行 {media_title} · {}", run.episode_label()),
                            )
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
                .unwrap_or_default();
            let run_id = run.id.clone();
            CardButton::new(
                format!("attention-{run_id}"),
                format!("处理 {title}：{}", run.message),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.overlay = super::super::state::Overlay::RunDrawer(run_id.clone());
                cx.notify();
            }))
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
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().text_size(px(32.)).child("运行"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 个进行中", active.len())),
                ),
        )
        .when(attention.is_empty() && active.is_empty(), |page| {
            page.child(
                EmptyState::new("runs-empty", "还没有运行记录")
                    .description("从媒体详情页点播后，这里会出现执行进度"),
            )
        })
        .when(!attention.is_empty(), |page| page.child(attention_row))
        .when(!active.is_empty(), |page| page.child(board))
}
